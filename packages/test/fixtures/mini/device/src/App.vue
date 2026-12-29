<script setup lang="ts">
import { ref } from "vue";
const phase = ref("Ready");
const adapterName = ref("No adapter selected");
const vendor = ref("—");
const result = ref("—");
const busy = ref(false);
async function test() {
  busy.value = true;
  result.value = "Waiting";
  phase.value = "Requesting adapter";
  try {
    const adapter = await navigator.gpu.requestAdapter();
    if (!adapter) {
      phase.value = "No GPU available";
      busy.value = false;
      return;
    }
    adapterName.value = adapter.info.description;
    vendor.value = adapter.info.vendor;
    phase.value = "Opening device";
    const device = await adapter.requestDevice();
    const buffer = device.createBuffer({ size: 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });
    const data = new Uint8Array(16);
    for (let i = 0; i < 16; i++) data[i] = 3 + i * 7;
    device.queue.writeBuffer(buffer, 0, data);
    phase.value = "Reading buffer";
    await buffer.mapAsync(GPUMapMode.READ);
    const bytes = new Uint8Array(buffer.getMappedRange());
    let matches = 0;
    for (let i = 0; i < 16; i++) if (bytes[i] === data[i]) matches++;
    result.value = matches + " / 16 bytes";
    buffer.unmap();
    buffer.destroy();
    device.destroy();
    phase.value = matches === 16 ? "Verified" : "Mismatch";
  } catch (e) {
    phase.value = "Could not open GPU";
    result.value = String(e);
  }
  busy.value = false;
}
</script>
<template>
  <main>
    <div class="top">
      <b>DEVICE TEST</b><span class="state">{{ phase }}</span>
    </div>
    <h1>WebGPU</h1>
    <section>
      <span class="name">Adapter</span><strong>{{ adapterName }}</strong>
    </section>
    <section>
      <span class="name">Vendor ID</span><strong>{{ vendor }}</strong>
    </section>
    <section>
      <span class="name">Buffer readback</span><strong>{{ result }}</strong>
    </section>
    <button @click="test" :disabled="busy">{{ busy ? "Checking…" : "Run test" }}</button>
  </main>
</template>
<style>
main {
  background: #121822;
  color: #ebeff5;
  height: 100%;
  display: flex;
  flex-direction: column;
  padding: 30px;
  font-family: system-ui;
  gap: 12px;
}
.top,
section {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.top {
  font-size: 12px;
  color: #99b9f1;
  letter-spacing: 1px;
}
.state {
  color: #82e8cd;
  border-radius: 20px;
  background: #193734;
  padding: 5px 12px;
}
h1 {
  font-size: 38px;
  font-weight: 650;
  margin: 2px 0 6px;
}
section {
  height: 46px;
  border-bottom: 1px solid #2c3545;
}
.name {
  color: #a7b6cb;
  font-size: 14px;
}
strong {
  font-size: 14px;
  color: #e3eaf2;
}
button {
  background: #9cd9ff;
  color: #152239;
  font-weight: 600;
  height: 46px;
  border-radius: 10px;
  margin-top: 12px;
}
button:disabled {
  opacity: 0.6;
}
</style>
