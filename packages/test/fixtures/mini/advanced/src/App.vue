<script setup lang="ts">
import { ref } from "vue";
import reply from "./reply.worklet.ts?worklet";

async function renderTone() {
  const ctx = new OfflineAudioContext(2, 4800, 48000);
  const oscillator = ctx.createOscillator();
  oscillator.type = "sine";
  oscillator.frequency.value = 1000;
  oscillator.connect(ctx.destination);
  oscillator.start(0);
  return { buffer: await ctx.startRendering(), ctx };
}

async function samples() {
  const { buffer } = await renderTone();
  return [0, 1]
    .map((channel) => {
      const data = buffer.getChannelData(channel);
      return [480, 486, 492, 504, 516].map((i) => Math.round(data[i]! * 1000)).join(" ");
    })
    .join(" / ");
}

async function renderTwice() {
  const ctx = new OfflineAudioContext({ length: 128, sampleRate: 48000 });
  const order: string[] = [];
  ctx.oncomplete = (event) => order.push("complete", String(event.renderedBuffer.length));
  const buffer = await ctx.startRendering();
  order.push("resolved", String(buffer.numberOfChannels));
  const second = ctx.startRendering().catch((e: unknown) => {
    if (!(e instanceof DOMException)) throw e;
    order.push(e.name);
  });
  order.push(ctx.state);
  await second;
  return order.join(" ");
}

async function offline() {
  const { buffer, ctx } = await renderTone();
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

async function worklet() {
  const ctx = new AudioContext();
  let answer: string;
  try {
    await ctx.audioWorklet.addModule(reply);
    const node = new AudioWorkletNode(ctx, "reply", { processorOptions: "reply:" });
    answer = await new Promise<string>((resolve, reject) => {
      node.onprocessorerror = () => reject(new Error("Processor failed"));
      node.port.onmessage = (event) => resolve(String(event.data));
      node.port.postMessage(42);
    });
  } finally {
    await ctx.close();
  }
  return answer + " " + ctx.state;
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
  const range = readback.getMappedRange();
  const words = new Uint32Array(range);
  const bytes = new Uint8Array(range, 4, 4);
  const output = words[0] + " " + words[1] + " " + words[2] + " " + words[3];
  bytes[0] = 42;
  const aliased = words[1] === 42;
  readback.unmap();
  const detached = range.byteLength === 0 && words.length === 0 && bytes.length === 0;
  let unmapped = "accepted";
  try {
    readback.getMappedRange();
  } catch (e) {
    if (!(e instanceof DOMException)) throw e;
    unmapped = e.name;
  }
  readback.destroy();
  source.destroy();
  result.destroy();
  device.destroy();
  if (!aliased) return "Mapped views did not alias";
  if (!detached) return "Mapped views survived unmap";
  if (unmapped !== "OperationError") return "Read after unmap " + unmapped;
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

function emptyRegion() {
  const ctx = new OffscreenCanvas(2, 2).getContext("2d");
  if (!ctx) return "No 2D context";
  try {
    ctx.getImageData(0, 0, 0, 1);
    return "accepted";
  } catch (e) {
    if (!(e instanceof DOMException)) throw e;
    return e.name + " " + e.code;
  }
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

async function readColor(db: IDBDatabase) {
  const reader = db.transaction("colors", "readonly");
  const done = committed(reader);
  const item: unknown = await requestResult(reader.objectStore("colors").get(7));
  await done;
  if (!item || typeof item !== "object" || !("color" in item) || !("value" in item)) return "Missing color";
  return item.color + " " + item.value;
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
  const color = await readColor(db);
  db.close();
  await requestResult(indexedDB.deleteDatabase(name));
  return color + " / " + source.value;
}

async function persisted() {
  const open = indexedDB.open("skathi-mini-restart", 1);
  let created = false;
  open.onupgradeneeded = () => {
    open.result.createObjectStore("colors").put({ color: "mint", value: 81 }, 7);
    created = true;
  };
  const db = await requestResult(open);
  if (created) {
    const tx = db.transaction("colors", "readwrite");
    const aborted = new Promise<void>((resolve, reject) => {
      tx.onabort = () => resolve();
      tx.oncomplete = () => reject(new Error("Aborted transaction committed"));
    });
    tx.objectStore("colors").put({ color: "red", value: 0 }, 7);
    tx.abort();
    await aborted;
  }
  const result = await readColor(db);
  db.close();
  return (created ? "stored " : "reopened ") + result;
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
  { name: "Offline samples", read: samples },
  { name: "Second render", read: renderTwice },
  { name: "Empty canvas region", read: emptyRegion },
  { name: "AudioWorklet", read: worklet },
  { name: "IndexedDB restart", read: persisted },
];
const runs = ref(0);
const heading = ref("Output");
const result = ref("Select a test");
function quit() {
  setTimeout(() => window.close(), 50);
}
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
    <button class="quit" @click="quit">Close</button>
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
  height: 36px;
  border-radius: 8px;
  color: #ecf4fd;
  background: #203046;
}
button:hover {
  background: #294669;
}
</style>
